//! The two downloads Settings offers at Ollama's default loopback address.

use std::collections::HashMap;

use kumochi_protocol::message::{OllamaCatalog, OllamaFile, OllamaModel, PullState};
use serde::Deserialize;
use tokio::time::{Instant, timeout_at};

use super::{
    About, Ask, Body, Budget, CATALOG_DEADLINE, Failure, Fence, LoopbackEndpoint,
    MAX_CATALOG_BYTES, MAX_LISTED, ModelTuning, Offered, answer, json_object, open, release,
    with_tags,
};

pub(crate) async fn discover(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
) -> Result<(Vec<Offered>, Option<OllamaCatalog>), Failure> {
    let by = Instant::now() + CATALOG_DEADLINE;
    let budget = &Budget::default();
    let (offers, tags) = with_tags(endpoint, fence, budget, by).await?;
    let Some(tags) = tags else {
        return Ok((offers, None));
    };
    let greeting = |bytes: &[u8]| (bytes == b"Ollama is running").then_some(());
    if answer(endpoint, fence, budget, by, Ask::Get("/"), greeting)
        .await
        .is_err()
    {
        return Ok((offers, None));
    }
    let Ok(about) = answer(
        endpoint,
        fence,
        budget,
        by,
        Ask::Get("/api/version"),
        json_object::<About>,
    )
    .await
    else {
        return Ok((offers, None));
    };
    let version = release(&about.version);
    let catalog = if version == [u32::MAX; 3] || about.version.contains('+') {
        None
    } else if version < [0, 40, 13] || about.version.contains('-') {
        Some(OllamaCatalog::Old)
    } else {
        Some(OllamaCatalog::Ready(OllamaModel::ALL.map(|model| {
            let digest = match model {
                OllamaModel::Light => {
                    "00ca45bf65a5c626104a906ec9b5f4cd2f576387dbcdefdb150e88d0b3bd7b2e"
                }
                OllamaModel::Balanced => {
                    "6114515d63c17436a7c0417d82820ac65ad643e2806c5a3c89cb62846436ed0b"
                }
            };
            let same = |id: &str| id.eq_ignore_ascii_case(model.tag());
            let mut entries = tags.models.iter().filter(|tag| same(&tag.model));
            match entries.next() {
                None if !offers.iter().any(|row| same(row.model.as_str())) => OllamaFile::Missing,
                Some(tag)
                    if tag
                        .digest
                        .as_ref()
                        .and_then(|d| serde_json::from_str::<&str>(d.get()).ok())
                        == Some(digest)
                        && entries.next().is_none() =>
                {
                    OllamaFile::Known
                }
                _ => OllamaFile::Untried,
            }
        })))
    };
    Ok((offers, catalog))
}

pub(crate) async fn download(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    model: OllamaModel,
    tuning: ModelTuning,
    update: impl Fn(PullState),
) -> PullState {
    match discover(endpoint, fence).await {
        Ok((_, Some(OllamaCatalog::Ready(files)))) => {
            if model.file(files) != OllamaFile::Missing {
                return PullState::Finished;
            }
        }
        Ok((_, Some(OllamaCatalog::Old))) => return PullState::Update,
        Err(Failure::Unreachable) => return PullState::Stopped,
        _ => return PullState::Failed,
    }
    let body = serde_json::json!({"model": model.tag(), "stream": true}).to_string();
    let by = Instant::now() + tuning.idle;
    let opened = timeout_at(by, open(endpoint, fence, by, Ask::Post("/api/pull", body))).await;
    let (mut conn, head) = match opened {
        Ok(Ok(pair)) => pair,
        Ok(Err(Failure::Unreachable)) => return PullState::Stopped,
        _ => return PullState::Interrupted,
    };
    let mut body = Body::new(head.framing);
    let mut stream = Stream::default();
    loop {
        let idle = if stream.checking {
            tuning.ollama_download
        } else {
            tuning.idle
        };
        match conn.next_ollama_progress(&mut body, idle).await {
            Ok(Some(n)) => {
                if let Err(state) = stream.feed(&conn.buf[..n], &update) {
                    return state;
                }
                conn.buf.drain(..n);
            }
            Ok(None) => return stream.end(head.status),
            Err(_) => return PullState::Interrupted,
        }
    }
}

#[derive(Default)]
struct Stream {
    line: Vec<u8>,
    layers: HashMap<String, u64>,
    done: u64,
    checking: bool,
    success: bool,
}

#[derive(Deserialize)]
struct Event {
    status: Option<String>,
    error: Option<String>,
    digest: Option<String>,
    total: Option<u64>,
    completed: Option<u64>,
}

impl Stream {
    fn feed(&mut self, bytes: &[u8], update: &impl Fn(PullState)) -> Result<(), PullState> {
        for piece in bytes.split_inclusive(|&b| b == b'\n') {
            if self.success || self.line.len() + piece.len() > MAX_CATALOG_BYTES {
                return Err(PullState::Interrupted);
            }
            self.line.extend_from_slice(piece);
            if piece.ends_with(b"\n") {
                self.event(update)?;
                self.line.clear();
            }
        }
        Ok(())
    }

    fn event(&mut self, update: &impl Fn(PullState)) -> Result<(), PullState> {
        let item: Event = json_object(&self.line).ok_or(PullState::Interrupted)?;
        if let Some(reason) = item.error {
            let reason = reason.to_ascii_lowercase();
            let has = |words: &[&str]| words.iter().any(|word| reason.contains(word));
            return Err(
                if has(&["no space left", "not enough space", "disk is full"]) {
                    PullState::DiskFull
                } else if has(&["newer version", "requires ollama", "update ollama"]) {
                    PullState::Update
                } else if has(&[
                    "no such host",
                    "network is unreachable",
                    "unreachable network",
                    "tls handshake timeout",
                    "no route to host",
                    "i/o timeout",
                ]) {
                    PullState::Offline
                } else if self.done == 0 {
                    PullState::Failed
                } else {
                    PullState::Interrupted
                },
            );
        }
        match item.status.as_deref().ok_or(PullState::Interrupted)? {
            "success" => self.success = true,
            "verifying sha256 digest" | "writing manifest" => {
                self.checking = true;
                update(PullState::Checking);
            }
            _ => {
                if let (Some(digest), Some(total), Some(done)) =
                    (item.digest, item.total, item.completed)
                {
                    if !digest.strip_prefix("sha256:").is_some_and(|hash| {
                        hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
                    }) || self.layers.len() >= MAX_LISTED && !self.layers.contains_key(&digest)
                        || done > total
                    {
                        return Err(PullState::Interrupted);
                    }
                    let prior = self.layers.entry(digest).or_default();
                    if done > *prior {
                        self.done = self
                            .done
                            .checked_add(done - *prior)
                            .ok_or(PullState::Interrupted)?;
                        *prior = done;
                        update(PullState::Downloading(self.done));
                    }
                }
            }
        }
        Ok(())
    }

    fn end(mut self, status: u16) -> PullState {
        if !self.line.is_empty()
            && let Err(state) = self.event(&|_| {})
        {
            return state;
        }
        if status != 200 {
            PullState::Failed
        } else if self.success {
            PullState::Finished
        } else {
            PullState::Interrupted
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn ollama_progress_counts_each_layer_once_and_requires_a_clean_end() {
        let bytes = include_bytes!("../../../../fixtures/local/synthetic-ollama-pull.ndjson");
        let mut stream = Stream::default();
        let seen = RefCell::new(Vec::new());
        let update = |state| seen.borrow_mut().push(state);
        let first = bytes.split_inclusive(|&b| b == b'\n').nth(1).unwrap();
        stream.feed(first, &update).unwrap();
        for byte in bytes {
            stream.feed(std::slice::from_ref(byte), &update).unwrap();
        }
        assert_eq!(stream.end(200), PullState::Finished);
        assert_eq!(
            &seen.into_inner()[..3],
            [
                PullState::Downloading(320_000_000),
                PullState::Downloading(1_099_627_808),
                PullState::Downloading(1_478_623_840),
            ]
        );
        for (body, expected) in [
            ("", PullState::Interrupted),
            ("{\"status\":\"pulling\"}\n", PullState::Interrupted),
            ("{\"status\":\"success\"}\n{}", PullState::Interrupted),
            ("{\"status\":\"success\"", PullState::Interrupted),
            (
                "{\"error\":\"write private-marker: no space left on device\"}",
                PullState::DiskFull,
            ),
            (
                "{\"error\":\"requires a newer version of Ollama\"}",
                PullState::Update,
            ),
            (
                "{\"error\":\"dial tcp: lookup private-marker: no such host\"}",
                PullState::Offline,
            ),
            ("{\"error\":\"unreachable network\"}", PullState::Offline),
            ("{\"error\":\"TLS handshake timeout\"}", PullState::Offline),
        ] {
            let mut stream = Stream::default();
            assert_eq!(
                match stream.feed(body.as_bytes(), &|_| {}) {
                    Ok(()) => stream.end(200),
                    Err(state) => state,
                },
                expected
            );
        }
    }
}
