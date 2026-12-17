//! Link previews: one bounded GET for a link the user asked to preview, reading only the page's
//! Open Graph title and description. Every address, before connecting and again on every
//! redirect, must be public: private, loopback, link-local and the rest of the special ranges
//! are refused, after DNS resolution too.
//!
//! The URL and the page's text are the user's content: no log line or error carries either.

#[cfg(test)]
mod tests;

#[cfg(test)]
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use kumochi_protocol::preview::{
    MAX_DESCRIPTION_CHARS, MAX_TITLE_CHARS, PreviewFailure, PreviewText,
};
use reqwest::header::{ACCEPT, ACCEPT_ENCODING, CONTENT_TYPE, LOCATION, USER_AGENT};
use reqwest::redirect::Policy;
use url::{Host, Url};

/// The most redirects one preview follows.
const MAX_REDIRECTS: usize = 5;
/// The most bytes one preview reads.
const MAX_BODY_BYTES: usize = 256 * 1024;
/// How long one preview may take, connection included.
const TOTAL: Duration = Duration::from_secs(10);
/// How long one connection may take.
const CONNECT: Duration = Duration::from_secs(5);

/// Loads one link's preview.
pub(crate) struct Fetcher {
    /// Tests reach only their own loopback fixture, at exactly this address.
    #[cfg(test)]
    fixture: Option<SocketAddr>,
    /// Tests shorten the deadline to watch it fire.
    #[cfg(test)]
    total: Option<Duration>,
    /// Tests resolve names to their own addresses instead of asking DNS.
    #[cfg(test)]
    names: Option<HashMap<String, Vec<SocketAddr>>>,
}

impl Fetcher {
    pub(crate) const fn new() -> Self {
        Self {
            #[cfg(test)]
            fixture: None,
            #[cfg(test)]
            total: None,
            #[cfg(test)]
            names: None,
        }
    }

    /// A fetcher whose only reachable address, besides the public internet, is `fixture`:
    /// tests bind a listener on `127.0.0.1:0` and talk to it.
    #[cfg(test)]
    fn fixture(fixture: SocketAddr) -> Self {
        Self {
            fixture: Some(fixture),
            total: None,
            names: None,
        }
    }

    /// The same fetcher with a shorter deadline than the real one.
    #[cfg(test)]
    fn deadline(mut self, total: Duration) -> Self {
        self.total = Some(total);
        self
    }

    /// The same fetcher, resolving `name` to `addresses` instead of asking DNS.
    #[cfg(test)]
    fn named(mut self, name: &str, addresses: Vec<SocketAddr>) -> Self {
        self.names
            .get_or_insert_with(HashMap::new)
            .insert(name.to_owned(), addresses);
        self
    }

    /// Loads the Open Graph title and description of `url`.
    ///
    /// # Errors
    /// Refuses a URL that isn't http(s) without credentials, an address that isn't public, or a
    /// redirect to either; fails on transport errors and timeouts; refuses a page over the body
    /// bound; and reports no preview when the page gives neither field.
    pub(crate) async fn load(&self, url: &str) -> Result<PreviewText, PreviewFailure> {
        // One absolute deadline for the whole preview, redirects included, set through the
        // platform's connect scope: the macOS TLS boundary reads it, and cancels with it.
        let by = tokio::time::Instant::now() + self.total();
        match crate::platform::connect_timeout_at(by, self.follow(url)).await {
            Ok(result) => result,
            Err(_) => Err(PreviewFailure::Failed),
        }
    }

    /// How long one preview may take.
    #[cfg_attr(
        not(test),
        expect(clippy::unused_self, reason = "tests shorten the deadline")
    )]
    fn total(&self) -> Duration {
        #[cfg(test)]
        if let Some(total) = self.total {
            return total;
        }
        TOTAL
    }

    async fn follow(&self, url: &str) -> Result<PreviewText, PreviewFailure> {
        // The macOS TLS boundary refuses a request outside the platform's connect scope.
        #[cfg(test)]
        assert!(
            crate::platform::in_connect_scope(),
            "a preview fetch runs under the connect scope"
        );
        let mut url = parse(url)?;
        for _ in 0..=MAX_REDIRECTS {
            let client = self.client(&url).await?;
            let response = client
                .get(url.clone())
                .header(ACCEPT, "text/html,application/xhtml+xml")
                // No decompression is built in, so the page is read as sent.
                .header(ACCEPT_ENCODING, "identity")
                .header(USER_AGENT, kumochi_protocol::constants::HTTP_USER_AGENT)
                .send()
                .await
                .map_err(|_| PreviewFailure::Failed)?;
            if response.status().is_redirection() {
                let location = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or(PreviewFailure::Failed)?;
                url = checked(url.join(location).map_err(|_| PreviewFailure::Refused)?)?;
                continue;
            }
            if !response.status().is_success() {
                return Err(PreviewFailure::Failed);
            }
            let mut text = read(response).await?;
            text.host = Some(authority(&url));
            return Ok(text);
        }
        Err(PreviewFailure::Refused)
    }

    /// The client for one hop: no proxy, no automatic redirect, and a domain pinned to the one
    /// checked address, so a second resolution can't change where it connects.
    async fn client(&self, url: &Url) -> Result<reqwest::Client, PreviewFailure> {
        let host = url.host_str().ok_or(PreviewFailure::Refused)?;
        let port = url.port_or_known_default().ok_or(PreviewFailure::Refused)?;
        let pin = self
            .pin(url.host().ok_or(PreviewFailure::Refused)?, host, port)
            .await?;
        #[cfg(test)]
        let builder = reqwest::Client::builder();
        #[cfg(not(test))]
        let builder =
            crate::platform::native_http_builder(crate::platform::TrustDiagnostics::Quiet)
                .map_err(|_| PreviewFailure::Failed)?;
        let builder = builder
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(CONNECT)
            .timeout(TOTAL);
        let builder = match pin {
            Some(addr) => builder.resolve(host, addr),
            None => builder,
        };
        builder.build().map_err(|_| PreviewFailure::Failed)
    }

    /// Checks the address `host:port` would reach, and returns the one a domain is pinned to.
    async fn pin(
        &self,
        host: Host<&str>,
        name: &str,
        port: u16,
    ) -> Result<Option<SocketAddr>, PreviewFailure> {
        match host {
            Host::Ipv4(ip) => self.check(SocketAddr::new(ip.into(), port)).map(|()| None),
            Host::Ipv6(ip) => self.check(SocketAddr::new(ip.into(), port)).map(|()| None),
            Host::Domain(_) => {
                if local_name(name) {
                    return Err(PreviewFailure::Refused);
                }
                // Tests answer from their own table instead of DNS.
                #[cfg(test)]
                let addresses = match self.names.as_ref().and_then(|names| names.get(name)) {
                    Some(addresses) => addresses
                        .iter()
                        .map(|address| SocketAddr::new(address.ip(), port))
                        .collect(),
                    None => lookup(name, port).await?,
                };
                #[cfg(not(test))]
                let addresses = lookup(name, port).await?;
                let first = *addresses.first().ok_or(PreviewFailure::Failed)?;
                // One refused address refuses the name: a server must not pick the private one.
                for address in addresses {
                    self.check(address)?;
                }
                Ok(Some(first))
            }
        }
    }

    #[cfg_attr(
        not(test),
        expect(
            clippy::unused_self,
            reason = "a fetcher's only state is the loopback fixture tests may reach"
        )
    )]
    fn check(&self, address: SocketAddr) -> Result<(), PreviewFailure> {
        #[cfg(test)]
        if self.fixture == Some(address) {
            return Ok(());
        }
        if special(address.ip()) {
            Err(PreviewFailure::Refused)
        } else {
            Ok(())
        }
    }
}

/// The addresses `name:port` resolves to.
async fn lookup(name: &str, port: u16) -> Result<Vec<SocketAddr>, PreviewFailure> {
    Ok(tokio::net::lookup_host((name, port))
        .await
        .map_err(|_| PreviewFailure::Failed)?
        .collect())
}

/// A URL a preview may request: http(s), a host, no credentials, and within the URL bound.
fn parse(text: &str) -> Result<Url, PreviewFailure> {
    checked(Url::parse(text).map_err(|_| PreviewFailure::Refused)?)
}

fn checked(mut url: Url) -> Result<Url, PreviewFailure> {
    if url.as_str().len() > kumochi_protocol::preview::MAX_URL_BYTES
        || !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        // The host shown with the answer is bounded on the wire: a host and port that cannot
        // fit are refused here, where every hop passes, not truncated there.
        || authority(&url).chars().count() > kumochi_protocol::preview::MAX_HOST_CHARS
    {
        return Err(PreviewFailure::Refused);
    }
    // The fragment is never sent, and a preview has no use for it.
    url.set_fragment(None);
    Ok(url)
}

/// Names that mean this machine whatever DNS says.
fn local_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("localhost") || name.to_ascii_lowercase().ends_with(".localhost")
}

/// Whether `ip` is one a preview must never reach: not a globally routable public address.
fn special(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => special_v4(ip),
        IpAddr::V6(ip) => special_v6(ip),
    }
}

fn special_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        // "This network", shared address space (carrier NAT), IETF protocol assignments,
        // benchmarking, and the reserved 240/4.
        || a == 0
        || (a == 100 && (64..=127).contains(&b))
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 198 && (b == 18 || b == 19))
        || a >= 240
}

fn special_v6(ip: Ipv6Addr) -> bool {
    if let Some(embedded) = ip.to_ipv4_mapped() {
        return special_v4(embedded);
    }
    let segments = ip.segments();
    let [a, b, ..] = segments;
    // NAT64's well-known prefix reaches the IPv4 it embeds.
    if a == 0x0064 && b == 0xff9b && segments[2..6] == [0, 0, 0, 0] {
        let embedded = Ipv4Addr::from((u32::from(segments[6]) << 16) | u32::from(segments[7]));
        return special_v4(embedded);
    }
    ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        // Unique local, link-local and the deprecated site-local.
        || (a & 0xfe00) == 0xfc00
        || (a & 0xffc0) == 0xfe80
        || (a & 0xffc0) == 0xfec0
        // Documentation, Teredo, and 6to4, which embed an IPv4 address or tunnel one.
        || (a == 0x2001 && b == 0x0db8)
        || (a == 0x2001 && b == 0)
        || a == 0x2002
}

/// The host a page was read from, with its port when it isn't the scheme's default.
fn authority(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// Reads a bounded HTML response's Open Graph text.
async fn read(response: reqwest::Response) -> Result<PreviewText, PreviewFailure> {
    let html = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(';').next().unwrap_or_default().trim())
        .is_some_and(|kind| {
            kind.eq_ignore_ascii_case("text/html")
                || kind.eq_ignore_ascii_case("application/xhtml+xml")
        });
    if !html {
        return Err(PreviewFailure::Empty);
    }
    let mut response = response;
    let mut body = Vec::new();
    // The metadata sits in the head, so a page over the bound is read up to it and parsed,
    // not refused: the bound caps what is kept, not what is shown.
    while body.len() < MAX_BODY_BYTES {
        let Some(chunk) = response.chunk().await.map_err(|_| PreviewFailure::Failed)? else {
            break;
        };
        let take = (MAX_BODY_BYTES - body.len()).min(chunk.len());
        body.extend_from_slice(&chunk[..take]);
    }
    let text = open_graph(&String::from_utf8_lossy(&body));
    if text.is_empty() {
        Err(PreviewFailure::Empty)
    } else {
        Ok(text)
    }
}

/// The first `og:title` and `og:description` in `html`, cleaned and bounded. The tokenizer
/// decodes entities in attribute values and is total over any prefix, however it was cut.
fn open_graph(html: &str) -> PreviewText {
    let mut tokenizer = Tokenizer::new(Metadata::default(), TokenizerOpts::default());
    let mut input = BufferQueue::default();
    input.push_back(StrTendril::from(html));
    // The tokenizer's result carries nothing: this sink runs no script.
    let _ = tokenizer.feed(&mut input);
    tokenizer.end();
    std::mem::take(&mut tokenizer.sink.text)
}

/// Collects the first Open Graph title and description from a page's tokens.
#[derive(Default)]
struct Metadata {
    text: PreviewText,
}

impl TokenSink for Metadata {
    type Handle = ();

    fn process_token(&mut self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let Token::TagToken(tag) = token else {
            return TokenSinkResult::Continue;
        };
        let name = tag.name.as_ref();
        let start = matches!(tag.kind, TagKind::StartTag);
        // A raw text element's content is text, as the tree builder tells the tokenizer: markup
        // written inside a script, a style or a textarea is not metadata.
        if start {
            let raw = if name.eq_ignore_ascii_case("title") || name.eq_ignore_ascii_case("textarea")
            {
                Some(RawKind::Rcdata)
            } else if name.eq_ignore_ascii_case("style")
                || name.eq_ignore_ascii_case("xmp")
                || name.eq_ignore_ascii_case("iframe")
                || name.eq_ignore_ascii_case("noembed")
                || name.eq_ignore_ascii_case("noframes")
            {
                Some(RawKind::Rawtext)
            } else if name.eq_ignore_ascii_case("script") {
                Some(RawKind::ScriptData)
            } else {
                None
            };
            if let Some(raw) = raw {
                return TokenSinkResult::RawData(raw);
            }
        }
        if !start || !name.eq_ignore_ascii_case("meta") {
            return TokenSinkResult::Continue;
        }
        let mut property = None;
        let mut content = None;
        for attr in &tag.attrs {
            let name = attr.name.local.as_ref();
            if name.eq_ignore_ascii_case("property") || name.eq_ignore_ascii_case("name") {
                property.get_or_insert(&attr.value);
            } else if name.eq_ignore_ascii_case("content") {
                content.get_or_insert(&attr.value);
            }
        }
        let (Some(property), Some(content)) = (property, content) else {
            return TokenSinkResult::Continue;
        };
        let (field, limit) = if property.eq_ignore_ascii_case("og:title") {
            (&mut self.text.title, MAX_TITLE_CHARS)
        } else if property.eq_ignore_ascii_case("og:description") {
            (&mut self.text.description, MAX_DESCRIPTION_CHARS)
        } else {
            return TokenSinkResult::Continue;
        };
        if field.is_none() {
            let cleaned = clean(content, limit);
            if !cleaned.is_empty() {
                *field = Some(cleaned);
            }
        }
        TokenSinkResult::Continue
    }
}

/// `value` with whitespace, controls and format characters folded, and at most `limit`
/// characters.
fn clean(value: &str, limit: usize) -> String {
    let mut out = String::with_capacity(value.len().min(limit * 4));
    let mut count = 0;
    let mut space = false;
    for c in value.chars() {
        if hidden(c) {
            continue;
        }
        if c.is_whitespace() || c.is_control() {
            space = !out.is_empty();
            continue;
        }
        if space {
            if count >= limit {
                break;
            }
            out.push(' ');
            count += 1;
            space = false;
        }
        if count >= limit {
            break;
        }
        out.push(c);
        count += 1;
    }
    out
}

/// Whether `c` is a format character that could reorder or hide the text around it.
fn hidden(c: char) -> bool {
    matches!(c,
        '\u{00AD}' | '\u{061C}' | '\u{180E}'
        | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}'
        | '\u{2066}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}'
        | '\u{1D173}'..='\u{1D17A}' | '\u{E0001}' | '\u{E0020}'..='\u{E007F}')
}
