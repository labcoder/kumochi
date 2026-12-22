//! A model server on this machine that speaks `OpenAI`'s Chat Completions: one streamed request
//! of the [`chat`](super::chat) wire to a loopback port, with no credential, over the model
//! transport the other routes share. No user can reach it while [`LOCAL_CHAT`] is off. See
//! docs/development/engines.md, "The local Chat Completions transport".
//!
//! [`LOCAL_CHAT`]: kumochi_protocol::constants::LOCAL_CHAT

pub(crate) mod catalog;
pub mod endpoint;

#[cfg(test)]
pub(crate) mod tests;

use std::fmt::Write as _;
use std::future::poll_fn;
use std::ops::ControlFlow;
use std::pin::pin;
use std::task::Poll;
use std::time::Duration;

use kumochi_protocol::message::{ErrorKey, LocalModelId, ModelSlug, UserError};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::time::{Instant, sleep_until, timeout_at};
use zeroize::Zeroizing;

use self::endpoint::LoopbackEndpoint;
use crate::config::tuning::ModelTuning;
use crate::connections::chat::reader::{Broken, End, Piece, Reader};
use crate::connections::chat::request::{ChatBody, Refused};
use crate::connections::model::budget::Budget;
use crate::connections::model::conn::{ModelConn, Upload};
use crate::connections::model::fence::{Fence, Fenced};
use crate::connections::model::wire::{Body, Media};
use crate::connections::model::{Lease, error};
use crate::context::ConnectionTag;

/// From asking for the grant to the stream's last byte; trickled bytes never extend it [guess:
/// warm recorded rounds ended in 5.4 to 13.4 s, a cold Ollama load took 137 s to its head].
pub const ROUND_DEADLINE: Duration = Duration::from_secs(120);
/// The longest wait for the local server to accept the connection [guess].
pub const CONNECT_DEADLINE: Duration = Duration::from_secs(3);

/// What names a local server wherever its model's own id can't go, since that can be a path: the
/// slug choices, pages and recipients carry, and the tag its runs are pinned to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Named {
    pub(crate) slug: ModelSlug,
    pub(crate) tag: ConnectionTag,
}

/// The name of the server at `endpoint` serving `model`, worked out from the two alone and never
/// saved: the same address and id always have the same name, and another server never has it, so a
/// choice made for one can't reach another.
pub(crate) fn named(endpoint: LoopbackEndpoint, model: &LocalModelId) -> Named {
    // An id has no control characters, so the newline ends the address.
    let digest = Sha256::digest(format!("{endpoint}\n{}", model.as_str()));
    let mut slug = "local-".to_owned();
    for byte in &digest[..24] {
        write!(slug, "{byte:02x}").expect("a String takes writes");
    }
    let tag = digest[..8].try_into().expect("eight bytes");
    Named {
        slug: ModelSlug::new(&slug).expect("hex digits are a slug"),
        // Zero names no server. Two servers sharing these eight bytes still differ in
        // `local_tags`, which refuses the second.
        tag: ConnectionTag(u64::from_be_bytes(tag).max(1)),
    }
}

/// Why a local round didn't complete. It carries no server text, only a status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    /// Local connections are switched off in this build; nothing was sent.
    #[error("local connections are switched off")]
    Dormant,
    /// The configured endpoint isn't a loopback address and port; nothing was sent.
    #[error("the local endpoint isn't a loopback address and port")]
    Endpoint,
    /// The request is one the wire can't carry, or the send's lease can't carry its picture;
    /// nothing was sent.
    #[error("the request body was refused")]
    Request,
    /// The coordinator answered Rebuild, or is gone; nothing was sent.
    #[error("the request must be built again")]
    Rebuild,
    /// The live-check request budget is spent; nothing was sent.
    #[error("the request budget is spent")]
    Spent,
    /// Nothing accepted the connection at the endpoint; nothing was sent.
    #[error("no local server answered")]
    Unreachable,
    /// The connection failed or stalled. Once a byte was written the request may have arrived,
    /// so it's never sent again on its own.
    #[error("the local connection failed")]
    Transport,
    /// The send's lease stopped admitting writes after one may have written.
    #[error("the send's lease stopped its writes")]
    Withheld,
    /// The server asks for authentication, which a local connection never sends.
    #[error("the local server asks for authentication")]
    AuthRequired,
    /// The server refused the request with this status.
    #[error("the local server refused the request (status {status})")]
    Refused {
        /// The HTTP status.
        status: u16,
    },
    /// The server reported an error inside the stream.
    #[error("the local server reported an error")]
    Provider,
    /// Bytes that aren't a Chat Completions stream this route takes, a redirect, or a cap passed.
    #[error("the local stream couldn't be read")]
    Protocol,
    /// The stream ended before `[DONE]`, or the body before its framing did.
    #[error("the local stream ended early")]
    Truncated,
    /// The model stopped at its length limit.
    #[error("the local answer ended incomplete")]
    Incomplete,
    /// The text wasn't taken in time.
    #[error("the local answer wasn't taken in time")]
    Backpressure,
    /// The round passed [`ROUND_DEADLINE`].
    #[error("the local round ran past its deadline")]
    Deadline,
    /// The server the round was built for was replaced or removed; nothing more is written or
    /// read on its connection.
    #[error("the local server was replaced")]
    Retired,
}

impl Failure {
    /// What the user is told. No local failure offers a sign-in, a cloud recovery or a Retry,
    /// which would resend under whatever route the thread has by then.
    #[must_use]
    pub fn user_error(self) -> UserError {
        match self {
            Self::Dormant => ErrorKey::LocalOff,
            Self::Retired => ErrorKey::LocalMoved,
            Self::Request => ErrorKey::RequestRefused,
            Self::Spent => ErrorKey::LiveBudgetSpent,
            Self::AuthRequired | Self::Refused { .. } | Self::Provider => ErrorKey::LocalRefused,
            Self::Incomplete => ErrorKey::LocalIncomplete,
            Self::Protocol => ErrorKey::LocalUnreadable,
            Self::Unreachable => ErrorKey::LocalNotAnswering,
            Self::Endpoint
            | Self::Rebuild
            | Self::Transport
            | Self::Withheld
            | Self::Truncated
            | Self::Backpressure
            | Self::Deadline => ErrorKey::LocalUnfinished,
        }
        .into()
    }
}

impl From<error::Failure> for Failure {
    fn from(failure: error::Failure) -> Self {
        match failure {
            error::Failure::Rebuild => Self::Rebuild,
            error::Failure::Withheld => Self::Withheld,
            error::Failure::Transport => Self::Transport,
            error::Failure::Truncated => Self::Truncated,
            _ => Self::Protocol,
        }
    }
}

impl From<Broken> for Failure {
    fn from(broken: Broken) -> Self {
        match broken {
            Broken::Protocol => Self::Protocol,
            Broken::Provider => Self::Provider,
            Broken::Incomplete => Self::Incomplete,
            Broken::Truncated => Self::Truncated,
        }
    }
}

impl From<Refused> for Failure {
    fn from(_: Refused) -> Self {
        Self::Request
    }
}

/// Where a round's pieces go: each in order, then, after each read, a wait until that read's
/// pieces are taken, which can stop the round.
pub(crate) trait Sink {
    /// The next piece of the stream; `Break` refuses it, ending the round there with
    /// [`Failure::Protocol`] before any later byte is read.
    fn piece(&mut self, piece: Piece<'_>) -> ControlFlow<()>;

    /// Waits until the pieces so far are taken, handing nothing on once `by` has passed; `Break`
    /// ends the round with [`Failure::Protocol`].
    fn taken(&mut self, by: Instant) -> impl Future<Output = ControlFlow<()>> + Send;
}

impl<F: FnMut(Piece<'_>)> Sink for F {
    fn piece(&mut self, piece: Piece<'_>) -> ControlFlow<()> {
        self(piece);
        ControlFlow::Continue(())
    }

    fn taken(&mut self, _: Instant) -> impl Future<Output = ControlFlow<()>> + Send {
        std::future::ready(ControlFlow::Continue(()))
    }
}

/// One send's state. Fields drop in declaration order, so the connection closes before the lease
/// settles.
struct Attempt<L: Lease> {
    conn: Option<ModelConn<Fenced<TcpStream>>>,
    lease: Option<L>,
}

impl<L: Lease> Drop for Attempt<L> {
    /// A lease still held here is told of a write once one was attempted; otherwise it settles
    /// unsent.
    fn drop(&mut self) {
        if let Some(lease) = &mut self.lease
            && self.conn.as_ref().is_some_and(|conn| conn.may_have_written)
        {
            lease.wrote();
        }
    }
}

/// Sends `body` to `endpoint` once `ask` grants a lease, and hands its pieces to `out`, then says how the stream ended. One
/// absolute [`ROUND_DEADLINE`] covers the grant, the connection, the upload, the response and
/// every wait on `out`. Dropping the future closes the connection before the lease settles;
/// nothing is retried or resent.
///
/// # Errors
/// Why the round didn't complete; see [`Failure`]. A pictured body under a lease without a
/// picture grant is `Request`, with nothing connected. Pieces handed out before a failure stay
/// handed out, and never count as a completed answer.
pub(crate) async fn stream<L: Lease>(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    body: &ChatBody,
    ask: impl Future<Output = Option<L>>,
    budget: &Budget,
    out: impl Sink,
) -> Result<End, Failure> {
    stream_by(endpoint, fence, body, ask, budget, out, ROUND_DEADLINE).await
}

async fn stream_by<L: Lease>(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    body: &ChatBody,
    ask: impl Future<Output = Option<L>>,
    budget: &Budget,
    out: impl Sink,
    deadline: Duration,
) -> Result<End, Failure> {
    let by = Instant::now() + deadline;
    // The deadline is polled first, so nothing ready after it passes can still run.
    tokio::select! {
        biased;
        () = sleep_until(by) => Err(Failure::Deadline),
        ended = fence.while_open(round(endpoint, fence, body, ask, budget, out, by)) => {
            ended.unwrap_or(Err(Failure::Retired))
        }
    }
}

async fn round<L: Lease>(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    body: &ChatBody,
    ask: impl Future<Output = Option<L>>,
    budget: &Budget,
    mut out: impl Sink,
    by: Instant,
) -> Result<End, Failure> {
    let request = request(endpoint, body);
    let lease = ask.await.ok_or(Failure::Rebuild)?;
    // A picture goes only under the coordinator's grant for it, which each write rechecks.
    if body.pictured() && !lease.carries_picture() {
        return Err(Failure::Request);
    }
    if Instant::now() >= by {
        return Err(Failure::Deadline);
    }
    if !budget.reserve() {
        return Err(Failure::Spent);
    }
    let tuning = ModelTuning::default();
    let mut attempt = Attempt {
        conn: None,
        lease: Some(lease),
    };
    let send_by = (Instant::now() + tuning.send).min(by);
    timeout_at(send_by, async {
        let connect_by = Instant::now() + CONNECT_DEADLINE;
        let mut opening = pin!(endpoint.connect());
        let connect = poll_fn(|cx| {
            fence
                .with(|| opening.as_mut().poll(cx))
                .unwrap_or(Poll::Ready(Err(Failure::Retired)))
        });
        let io = timeout_at(connect_by, connect)
            .await
            .map_err(|_| Failure::Unreachable)??;
        // A connection that completes as its cap passes is still too late.
        if Instant::now() >= connect_by {
            return Err(Failure::Unreachable);
        }
        let conn = attempt
            .conn
            .insert(ModelConn::new(Fenced(io, fence.clone())));
        match upload(conn, &request, attempt.lease.as_ref(), send_by).await? {
            Upload::Flushed => Ok(()),
            Upload::Refused(head) => Err(refused(head.status)),
        }
    })
    .await
    .map_err(|_| Failure::Transport)??;
    if let Some(mut lease) = attempt.lease.take() {
        lease.wrote();
    }
    let conn = attempt
        .conn
        .as_mut()
        .expect("a flushed upload holds its connection");
    let head = conn.head(tuning.idle).await?;
    if head.status != 200 {
        return Err(refused(head.status));
    }
    if head.media != Media::EventStream {
        return Err(Failure::Protocol);
    }
    let mut body = Body::new(head.framing);
    let mut reader = Reader::default();
    while let Some(length) = conn.next(&mut body, tuning.idle).await? {
        let mut emitted = false;
        let fed = reader.feed(&conn.buf[..length], &mut |piece| {
            emitted = true;
            out.piece(piece)
        });
        conn.buf.drain(..length);
        // Pieces parsed past the round's deadline are cut with it, even beside a parse failure.
        if Instant::now() >= by {
            return Err(Failure::Deadline);
        }
        // The sink already holds this read's pieces, so a failure in it needs no wait.
        fed?;
        if emitted {
            taken_within(&mut out, tuning.backpressure, by).await?;
        }
    }
    Ok(reader.finish()?)
}

/// The whole request to `endpoint`: fixed text, the endpoint's own authority and the body. It
/// has no credential of any kind.
fn request(endpoint: LoopbackEndpoint, body: &ChatBody) -> Zeroizing<Vec<u8>> {
    let json = body.json();
    let head = format!(
        "POST /v1/chat/completions HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\n\
         Accept: text/event-stream\r\nAccept-Encoding: identity\r\nConnection: close\r\n\
         Content-Length: {}\r\n\r\n",
        endpoint.authority(),
        json.len()
    );
    let mut bytes = Zeroizing::new(Vec::with_capacity(head.len() + json.len()));
    bytes.extend_from_slice(head.as_bytes());
    bytes.extend_from_slice(json);
    bytes
}

/// Waits for `out` to take its pieces within `wait`, and never past the round's `deadline`; the
/// sink hands nothing on past the earlier cutoff, even when room opens on the same poll.
pub(crate) async fn taken_within(
    out: &mut impl Sink,
    wait: Duration,
    deadline: Instant,
) -> Result<(), Failure> {
    let by = (Instant::now() + wait).min(deadline);
    match timeout_at(by, out.taken(by)).await {
        Err(_) if by == deadline => Err(Failure::Deadline),
        Err(_) => Err(Failure::Backpressure),
        Ok(ControlFlow::Break(())) => Err(Failure::Protocol),
        Ok(ControlFlow::Continue(())) => Ok(()),
    }
}

/// Writes `request`, each write admitted by `lease` and only before `send_by`, which a socket
/// that turns writable late can't outrun. A write refused by the cutoff is `Transport`, never a
/// retryable `Rebuild`.
async fn upload<Io: AsyncRead + AsyncWrite + Unpin, L: Lease>(
    conn: &mut ModelConn<Io>,
    request: &[u8],
    lease: Option<&L>,
    send_by: Instant,
) -> Result<Upload, Failure> {
    let admit = || {
        (Instant::now() < send_by)
            .then(|| lease.and_then(Lease::admit))
            .flatten()
    };
    match conn.upload(request, admit).await {
        Err(error::Failure::Rebuild | error::Failure::Withheld) if Instant::now() >= send_by => {
            Err(Failure::Transport)
        }
        uploaded => uploaded.map_err(Failure::from),
    }
}

/// What a final head other than 200 means. Its body is never read: only the status counts. Each
/// recorded refusal is framed, so the shared head parser reads its status; an unframed one is
/// `Protocol` there first.
fn refused(status: u16) -> Failure {
    match status {
        401 | 403 => Failure::AuthRequired,
        400.. => Failure::Refused { status },
        _ => Failure::Protocol,
    }
}
