//! Synthetic fixtures follow the public Models API reference, checked 2026-11-05:
//! <https://platform.claude.com/docs/en/api/models/list>.
//! Known exact ids use the active-model facts checked on the same date, and on 2026-12-22 for
//! Opus 5.6, Sonnet 5.6 and Fable 5.2:
//! <https://platform.claude.com/docs/en/models/overview>,
//! <https://platform.claude.com/docs/en/build-with-claude/pdf-support>,
//! <https://platform.claude.com/docs/en/agents-and-tools/tool-use/fine-grained-tool-streaming>,
//! <https://platform.claude.com/docs/en/build-with-claude/effort>.
//! The key connection intersects these candidates with the signed reviews for this Messages
//! format, or the built-ins before a review. Streaming requires eager input streaming on the tool.
//! Image input alone is the entry's own `capabilities.image_input.supported`, in the same
//! reference, checked 2026-11-20.
//! Effort uses the entry's per-level `capabilities.effort` flags in that reference, checked
//! 2026-12-15. The known models use adaptive thinking when `thinking` is omitted; on the three
//! newest it can't be turned off. The rules their requests must keep:
//! docs/development/anthropic-messages.md, "Models that refuse a changed history".

use zeroize::Zeroizing;

use kumochi_protocol::Secret;
use kumochi_protocol::message::{Effort, EffortSet, KeyRejection, ModelInfo, ModelName, ModelSlug};
use serde::Deserialize;
use serde::de::IgnoredAny;

use super::fence::Fenced;
use super::key::AnthropicKey;
use super::tls::{AnthropicConnect, HOST};
use crate::connections::http_client::MAX_BODY_BYTES;
use crate::connections::model::{
    IDLE,
    conn::{ModelConn, Upload},
    wire::Body as WireBody,
};
use crate::json::rows;

pub(crate) const BUILT_INS: &[&str] = &[
    "claude-fable-5-2",
    "claude-opus-5-6",
    "claude-sonnet-5-6",
    "claude-fable-5-1",
    "claude-opus-5-5",
    "claude-sonnet-5-5",
    "claude-haiku-5-5",
];

/// Brain-local support flags, false until support has been established.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// Image input is supported.
    pub images: bool,
    /// PDF input is supported.
    pub pdfs: bool,
    /// Tool arguments can arrive incrementally.
    pub tool_argument_streaming: bool,
}

/// A bounded display model and the brain's conservative capability facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogModel {
    /// The existing wire representation, whose Debug redacts names and ids.
    pub info: ModelInfo,
    /// Support known to the brain, never inferred from the id.
    pub capabilities: Capabilities,
}

/// A closed check outcome; no provider error text is retained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CheckError {
    /// Authentication or authorization was refused.
    #[error("Anthropic key refused")]
    Rejected(KeyRejection),
    /// Keep the key and offer a later check.
    #[error("Anthropic key unconfirmed")]
    Unconfirmed,
}

#[derive(Deserialize)]
struct Body {
    data: Vec<IgnoredAny>,
    has_more: bool,
}

#[derive(Deserialize)]
struct Entry {
    #[serde(rename = "type")]
    kind: String,
    id: String,
    display_name: String,
    /// Read leniently: a malformed or missing object means no capability, never a failed Check.
    /// Taken from the literal entry, not through serde, which reads `serde_json`'s raw-value marker.
    #[serde(skip)]
    capabilities: Option<serde_json::Value>,
}

impl Entry {
    /// Whether the entry itself says the model takes image content blocks: only a literal `true`.
    fn takes_images(&self) -> bool {
        self.capabilities
            .as_ref()
            .and_then(|capabilities| capabilities.pointer("/image_input/supported"))
            == Some(&serde_json::Value::Bool(true))
    }

    fn efforts(&self) -> Option<EffortSet> {
        let effort = self.capabilities.as_ref()?.get("effort")?;
        if effort["supported"].as_bool() != Some(true) {
            return None;
        }
        EffortSet::new(
            [
                (Effort::Low, "low"),
                (Effort::Medium, "medium"),
                (Effort::High, "high"),
                (Effort::XHigh, "xhigh"),
                (Effort::Max, "max"),
            ]
            .into_iter()
            .filter_map(|(level, name)| {
                (effort[name]["supported"].as_bool() == Some(true)).then_some(level)
            }),
        )
    }
}

#[derive(Deserialize)]
struct ErrorBody {
    error: ProviderError,
}

#[derive(Deserialize)]
struct ProviderError {
    #[serde(rename = "type")]
    kind: String,
    message: Secret<Zeroizing<String>>,
}

pub(super) async fn read_fenced(
    connect: &Fenced<impl AnthropicConnect>,
    key: &Secret<AnthropicKey>,
    by: tokio::time::Instant,
    admit: impl Fn() -> Option<()>,
) -> Result<Vec<CatalogModel>, CheckError> {
    let head =
        format!("GET /v1/models?limit=65 HTTP/1.1\r\nHost: {HOST}\r\nAuthorization: Bearer ");
    let parts: [&[u8]; 3] = [
        head.as_bytes(),
        key.expose().as_str().as_bytes(),
        b"\r\nanthropic-version: 2023-06-01\r\nAccept: application/json\r\n\
          Accept-Encoding: identity\r\nConnection: close\r\n\r\n",
    ];
    let mut request = Zeroizing::new(Vec::with_capacity(
        parts.iter().map(|part| part.len()).sum(),
    ));
    for part in parts {
        request.extend_from_slice(part);
    }
    let mut conn = ModelConn::new(
        crate::platform::connect_scope(by, None, connect.connect_while(&admit))
            .await
            .map_err(|_| CheckError::Unconfirmed)?,
    );
    let head = match conn
        .upload(&request, admit)
        .await
        .map_err(|_| CheckError::Unconfirmed)?
    {
        Upload::Flushed => conn.head(IDLE).await.map_err(|_| CheckError::Unconfirmed)?,
        Upload::Refused(head) => head,
    };
    drop(request);
    if !matches!(head.status, 200 | 400) {
        return catalog(head.status, &[]);
    }
    let mut wire = WireBody::new(head.framing);
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(len) = conn
        .next(&mut wire, IDLE)
        .await
        .map_err(|_| CheckError::Unconfirmed)?
    {
        if len > MAX_BODY_BYTES - bytes.len() {
            return Err(CheckError::Unconfirmed);
        }
        bytes.extend_from_slice(&conn.buf[..len]);
        conn.buf.drain(..len);
    }
    catalog(head.status, &bytes)
}

fn catalog(status: u16, bytes: &[u8]) -> Result<Vec<CatalogModel>, CheckError> {
    if bytes.len() > MAX_BODY_BYTES {
        return Err(CheckError::Unconfirmed);
    }
    match status {
        200 => {}
        401 | 403 => return Err(CheckError::Rejected(KeyRejection::Refused)),
        400 => {
            if serde_json::from_slice::<ErrorBody>(bytes).is_ok_and(|body| {
                body.error.kind == "invalid_request_error"
                    && body
                        .error
                        .message
                        .expose()
                        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
                        .any(|word| word == "anthropic-workspace-id")
            }) {
                return Err(CheckError::Rejected(KeyRejection::WorkspaceRequired));
            }
            return Err(CheckError::Unconfirmed);
        }
        _ => return Err(CheckError::Unconfirmed),
    }
    let body: Body = serde_json::from_slice(bytes).map_err(|_| CheckError::Unconfirmed)?;
    if body.has_more || body.data.len() > 64 {
        return Err(CheckError::Unconfirmed);
    }
    let entries = std::str::from_utf8(bytes)
        .ok()
        .and_then(|body| rows(body, "data"))
        .ok_or(CheckError::Unconfirmed)?;
    let mut seen = std::collections::HashSet::new();
    let mut models = Vec::with_capacity(entries.len());
    for row in &entries {
        let mut entry = Entry::deserialize(row).map_err(|_| CheckError::Unconfirmed)?;
        entry.capabilities = row.get("capabilities").cloned();
        let slug = ModelSlug::new(&entry.id).map_err(|_| CheckError::Unconfirmed)?;
        let display_name =
            ModelName::new(&entry.display_name).map_err(|_| CheckError::Unconfirmed)?;
        if entry.kind != "model" || !seen.insert(entry.id.clone()) {
            return Err(CheckError::Unconfirmed);
        }
        let known = BUILT_INS.contains(&entry.id.as_str());
        if !known && !compatible(row) {
            continue;
        }
        let images = entry.takes_images();
        models.push(CatalogModel {
            info: ModelInfo {
                slug,
                display_name,
                supported_efforts: entry.efforts(),
            },
            capabilities: Capabilities {
                images,
                pdfs: known,
                tool_argument_streaming: known,
            },
        });
    }
    models.sort_by_key(|model| !BUILT_INS.contains(&model.info.slug.as_str()));
    Ok(models)
}

fn compatible(row: &serde_json::Value) -> bool {
    let thinking = &row["capabilities"]["thinking"];
    row["lifecycle"] == "active"
        && row["max_tokens"]
            .as_u64()
            .is_some_and(|limit| limit >= super::request::MAX_TOKENS)
        && thinking["supported"] == true
        && thinking["types"]["adaptive"]["supported"] == true
}

#[cfg(test)]
#[path = "models_tests.rs"]
mod tests;
